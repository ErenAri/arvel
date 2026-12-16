#define _CRT_SECURE_NO_WARNINGS
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
typedef SOCKET sock_t;
#define INVALID_SOCK INVALID_SOCKET
#define close_sock(s) closesocket(s)
#else
#include <arpa/inet.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <sys/socket.h>
#include <unistd.h>
typedef int sock_t;
#define INVALID_SOCK (-1)
#define close_sock(s) close(s)
#endif

static std::mutex g_mu;
static std::unordered_map<std::string, std::string> g_store;
static std::atomic<bool> g_stop{false};
static std::atomic<sock_t> g_listener{INVALID_SOCK};

static void handle_client(sock_t fd) {
    int one = 1;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, reinterpret_cast<const char*>(&one), sizeof(one));
    std::string inbuf;
    inbuf.reserve(16384);
    std::string outbuf;
    outbuf.reserve(16384);
    char tmp[16384];

    for (;;) {
        int n = static_cast<int>(recv(fd, tmp, sizeof(tmp), 0));
        if (n <= 0) break;
        inbuf.append(tmp, static_cast<size_t>(n));
        outbuf.clear();

        size_t pos = 0;
        bool do_shutdown = false;
        while (pos < inbuf.size()) {
            if (inbuf[pos] != '*') break;
            size_t crlf = inbuf.find("\r\n", pos);
            if (crlf == std::string::npos) break;
            int nargs = std::atoi(inbuf.c_str() + pos + 1);
            size_t cur = crlf + 2;
            std::string args[4];
            bool complete = true;
            for (int i = 0; i < nargs; i++) {
                if (cur >= inbuf.size() || inbuf[cur] != '$') { complete = false; break; }
                size_t l_end = inbuf.find("\r\n", cur);
                if (l_end == std::string::npos) { complete = false; break; }
                int blen = std::atoi(inbuf.c_str() + cur + 1);
                cur = l_end + 2;
                if (cur + static_cast<size_t>(blen) + 2 > inbuf.size()) { complete = false; break; }
                if (i < 4) args[i].assign(inbuf.data() + cur, static_cast<size_t>(blen));
                cur += static_cast<size_t>(blen) + 2;
            }
            if (!complete) break;
            pos = cur;

            if (nargs >= 1) {
                const std::string& cmd = args[0];
                if (cmd == "PING") {
                    outbuf.append("+PONG\r\n");
                } else if (cmd == "SET" && nargs >= 3) {
                    std::lock_guard<std::mutex> lk(g_mu);
                    g_store[args[1]] = args[2];
                    outbuf.append("+OK\r\n");
                } else if (cmd == "GET" && nargs >= 2) {
                    std::string val;
                    bool found = false;
                    {
                        std::lock_guard<std::mutex> lk(g_mu);
                        auto it = g_store.find(args[1]);
                        if (it != g_store.end()) { found = true; val = it->second; }
                    }
                    if (!found) {
                        outbuf.append("$-1\r\n");
                    } else {
                        outbuf.push_back('$');
                        outbuf.append(std::to_string(val.size()));
                        outbuf.append("\r\n");
                        outbuf.append(val);
                        outbuf.append("\r\n");
                    }
                } else if (cmd == "DEL" && nargs >= 2) {
                    size_t erased = 0;
                    {
                        std::lock_guard<std::mutex> lk(g_mu);
                        erased = g_store.erase(args[1]);
                    }
                    outbuf.append(erased ? ":1\r\n" : ":0\r\n");
                } else if (cmd == "INCR" && nargs >= 2) {
                    int64_t nv = 1;
                    {
                        std::lock_guard<std::mutex> lk(g_mu);
                        auto it = g_store.find(args[1]);
                        if (it != g_store.end()) nv = std::atoll(it->second.c_str()) + 1;
                        g_store[args[1]] = std::to_string(nv);
                    }
                    outbuf.push_back(':');
                    outbuf.append(std::to_string(nv));
                    outbuf.append("\r\n");
                } else if (cmd == "SHUTDOWN" || cmd == "QUIT") {
                    outbuf.append("+OK\r\n");
                    do_shutdown = true;
                } else {
                    outbuf.append("-ERR unknown\r\n");
                }
            }
        }
        if (pos > 0) inbuf.erase(0, pos);
        if (!outbuf.empty()) {
            size_t sent = 0;
            while (sent < outbuf.size()) {
                int w = static_cast<int>(send(fd, outbuf.data() + sent, static_cast<int>(outbuf.size() - sent), 0));
                if (w <= 0) break;
                sent += static_cast<size_t>(w);
            }
        }
        if (do_shutdown) {
            g_stop.store(true);
            sock_t ls = g_listener.exchange(INVALID_SOCK);
            if (ls != INVALID_SOCK) {
#ifndef _WIN32
                ::shutdown(ls, SHUT_RDWR);
#endif
                close_sock(ls);
            }
            break;
        }
    }
    close_sock(fd);
}

int main(int argc, char** argv) {
#ifdef _WIN32
    WSADATA wsa;
    WSAStartup(MAKEWORD(2, 2), &wsa);
#endif
    int port = argc > 1 ? std::atoi(argv[1]) : (std::getenv("OSS_RESP2_PORT") ? std::atoi(std::getenv("OSS_RESP2_PORT")) : 16379);
    sock_t ls = socket(AF_INET, SOCK_STREAM, 0);
    int one = 1;
    setsockopt(ls, SOL_SOCKET, SO_REUSEADDR, reinterpret_cast<const char*>(&one), sizeof(one));
    struct sockaddr_in addr;
    std::memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons(static_cast<uint16_t>(port));
    if (bind(ls, reinterpret_cast<struct sockaddr*>(&addr), sizeof(addr)) != 0) return 1;
    if (listen(ls, 128) != 0) return 1;
    socklen_t alen = sizeof(addr);
    getsockname(ls, reinterpret_cast<struct sockaddr*>(&addr), &alen);
    int actual_port = ntohs(addr.sin_port);
    g_listener.store(ls);
    std::printf("RESP2_READY port=%d\n", actual_port);
    std::fflush(stdout);

    std::vector<std::thread> workers;
    while (!g_stop.load()) {
        sock_t cfd = accept(ls, nullptr, nullptr);
        if (cfd == INVALID_SOCK) break;
        workers.emplace_back(handle_client, cfd);
    }
    for (auto& t : workers) {
        if (t.joinable()) t.join();
    }
    sock_t rem_ls = g_listener.exchange(INVALID_SOCK);
    if (rem_ls != INVALID_SOCK) {
        close_sock(rem_ls);
    }
    std::printf("RESP2_DONE open_sockets=0\n");
    std::fflush(stdout);
#ifdef _WIN32
    WSACleanup();
#endif
    return 0;
}
