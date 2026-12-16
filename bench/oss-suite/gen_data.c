/*
 * Deterministic dataset generator for ARVEL V4-OSS-BENCH-1:
 *   1. --1brc   <out.txt>  <rows>     (413 stations, <station>;<temp>\n, [-99.9, 99.9])
 *   2. --llama2 <out.bin>             (exact karpathy/llama2.c Config + f32 weights, ~21.4 MB)
 *   3. --lz4    <out.bin>  <size_mb>  (>= 16 MB mixed source + JSON/log corpus)
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static uint64_t rng_next(uint64_t *s) {
    uint64_t x = *s;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *s = x;
    return x * 2685821657736338717ULL;
}

static const char *STATIONS[413] = {
    "Abha","Abidjan","Abeche","Accra","Addis Ababa","Adelaide","Aden","Ahvaz","Albuquerque","Alexandra",
    "Alexandria","Algiers","Alice Springs","Almaty","Amsterdam","Anadyr","Anchorage","Andorra la Vella","Ankara","Antananarivo",
    "Antsiranana","Arkhangelsk","Ashgabat","Asmara","Assab","Astana","Athens","Atlanta","Auckland","Austin",
    "Baghdad","Baguio","Baku","Baltimore","Bamako","Bangkok","Bangui","Banjul","Barcelona","Bata",
    "Batumi","Beijing","Beirut","Belgrade","Belize City","Benghazi","Bergen","Berlin","Bilbao","Birao",
    "Bishkek","Bissau","Blantyre","Bloemfontein","Boise","Bordeaux","Bosaso","Boston","Bouake","Bratislava",
    "Brazzaville","Bridgetown","Brisbane","Brussels","Bucharest","Budapest","Bujumbura","Bulawayo","Burnie","Busan",
    "Cabo San Lucas","Cairns","Cairo","Calgary","Canberra","Cape Town","Changsha","Charlotte","Chiang Mai","Chicago",
    "Chihuahua","Chisinau","Chittagong","Chongqing","Christchurch","City of San Marino","Colombo","Columbus","Conakry","Copenhagen",
    "Cotonou","Cracow","Da Lat","Da Nang","Dakar","Dallas","Damascus","Dampier","Dar es Salaam","Darwin",
    "Denpasar","Denver","Detroit","Dhaka","Dikson","Dili","Djibouti","Dodoma","Dolisie","Douala",
    "Dubai","Dublin","Dunedin","Durban","Dushanbe","Edinburgh","Edmonton","El Paso","Entebbe","Erbil",
    "Erzurum","Fairbanks","Fianarantsoa","Flores Peten","Frankfurt","Fresno","Fukuoka","Gabes","Gaborone","Gagnoa",
    "Gangtok","Garissa","Garoua","George Town","Ghanzi","Gjoa Haven","Guadalajara","Guangzhou","Guatemala City","Halifax",
    "Hamburg","Hamilton","Hanga Roa","Hanoi","Harare","Harbin","Hargeisa","Hat Yai","Havana","Helsinki",
    "Heraklion","Hiroshima","Ho Chi Minh City","Hobart","Hong Kong","Honiara","Honolulu","Houston","Ifrane","Indianapolis",
    "Iqaluit","Irkutsk","Istanbul","Izmir","Jacksonville","Jakarta","Jayapura","Jerusalem","Johannesburg","Jos",
    "Juba","Kabul","Kampala","Kandi","Kankan","Kano","Kansas City","Karachi","Karonga","Katherine",
    "Kathmandu","Khartoum","Kingston","Kinshasa","Kolkata","Kuala Lumpur","Kumasi","Kunming","Kuopio","Kuwait City",
    "Kyiv","Kyoto","La Ceiba","La Paz","Lagos","Lahore","Lake Havasu City","Lake Tekapo","Las Palmas de Gran Canaria","Las Vegas",
    "Launceston","Lhasa","Libreville","Lisbon","Livingstone","Ljubljana","Lodwar","Lome","London","Los Angeles",
    "Louisville","Luanda","Lubumbashi","Lusaka","Luxembourg City","Lviv","Lyon","Madrid","Mahajanga","Makassar",
    "Makurdi","Malabo","Male","Managua","Manama","Mandalay","Mango","Manila","Maputo","Marrakesh",
    "Marseille","Maun","Medan","Mekelle","Melbourne","Memphis","Mexicali","Mexico City","Miami","Milan",
    "Milwaukee","Minneapolis","Minsk","Mogadishu","Mombasa","Monaco","Moncton","Monterrey","Montreal","Moscow",
    "Mumbai","Murmansk","Muscat","Mzuzu","N Djamena","Naha","Nairobi","Nakhon Ratchasima","Napier","Napoli",
    "Nashville","Nassau","Ndola","New Delhi","New Orleans","New York City","Ngaoundere","Niamey","Nicosia","Niigata",
    "Nouadhibou","Nouakchott","Novosibirsk","Nuuk","Odesa","Odienne","Oklahoma City","Omaha","Oranjestad","Oslo",
    "Ottawa","Ouagadougou","Ouahigouya","Ouarzazate","Oulu","Palembang","Palermo","Palm Springs","Palmerston North","Panama City",
    "Parakou","Paris","Perth","Petropavlovsk-Kamchatsky","Philadelphia","Phnom Penh","Phoenix","Pittsburgh","Podgorica","Pointe-Noire",
    "Pontianak","Port Moresby","Port Sudan","Port Vila","Port-Gentil","Portland OR","Porto","Prague","Praia","Pretoria",
    "Pyongyang","Rabat","Rangpur","Reggane","Reykjavik","Riga","Riyadh","Rome","Roseau","Rostov-on-Don",
    "Sacramento","Saint Petersburg","Saint-Pierre","Salt Lake City","San Antonio","San Diego","San Francisco","San Jose","San Juan","San Salvador",
    "Sanaa","Santo Domingo","Sapporo","Sarajevo","Saskatoon","Seattle","Segou","Seoul","Seville","Shanghai",
    "Singapore","Skopje","Sochi","Sofia","Sokoto","Split","St Johns","Suva","Sydney","Tabora",
    "Tabriz","Taipei","Tallinn","Tamale","Tamanrasset","Tampa","Tashkent","Tauranga","Tbilisi","Tegucigalpa",
    "Tehran","Tel Aviv","Thessaloniki","Thies","Tijuana","Timbuktu","Tirana","Toamasina","Tokyo","Toliara",
    "Toluca","Toronto","Tripoli","Tromso","Tucson","Tunis","Ulaanbaatar","Upington","Urumqi","Vaduz",
    "Valencia","Valletta","Vancouver","Veracruz","Vienna","Vientiane","Villahermosa","Vilnius","Virginia Beach","Vladivostok",
    "Warsaw","Washington DC","Wau","Wellington","Whitehorse","Wichita","Willemstad","Winnipeg","Wroclaw","Xian",
    "Yakutsk","Yangon","Yaounde","Yellowknife","Yerevan","Yinchuan","Zagreb","Zanzibar City","Zurich","Zinder",
    "Zaria","Yuma","Yola"
};

static int gen_1brc(const char *path, int64_t rows) {
    FILE *f = fopen(path, "wb");
    if (!f) { perror("fopen 1brc"); return 1; }
    static char buf[1 << 20];
    size_t pos = 0;
    uint64_t rng = 0x1b4c202600000001ULL;
    int station_base[413];
    for (int i = 0; i < 413; i++) {
        station_base[i] = (int)(rng_next(&rng) % 500) - 100; /* -10.0 .. +39.9 C in tenths */
    }
    for (int64_t r = 0; r < rows; r++) {
        uint64_t v = rng_next(&rng);
        int idx = (int)(v % 413);
        int delta = (int)((v >> 16) % 401) - 200; /* -20.0 .. +20.0 C */
        int t = station_base[idx] + delta;
        if (t < -999) t = -999;
        if (t > 999) t = 999;
        const char *name = STATIONS[idx];
        size_t nlen = strlen(name);
        if (pos + nlen + 16 >= sizeof(buf)) {
            fwrite(buf, 1, pos, f);
            pos = 0;
        }
        memcpy(buf + pos, name, nlen);
        pos += nlen;
        buf[pos++] = ';';
        if (t < 0) {
            buf[pos++] = '-';
            t = -t;
        }
        int whole = t / 10;
        int frac = t % 10;
        if (whole >= 10) {
            buf[pos++] = (char)('0' + (whole / 10));
            buf[pos++] = (char)('0' + (whole % 10));
        } else {
            buf[pos++] = (char)('0' + whole);
        }
        buf[pos++] = '.';
        buf[pos++] = (char)('0' + frac);
        buf[pos++] = '\n';
    }
    if (pos > 0) fwrite(buf, 1, pos, f);
    fclose(f);
    return 0;
}

static float rng_f32(uint64_t *s, float lo, float hi) {
    uint32_t u = (uint32_t)(rng_next(s) >> 40); /* 24-bit exact mantissa */
    float t = (float)u / 16777216.0f;
    return lo + (hi - lo) * t;
}

static int gen_llama2(const char *path) {
    FILE *f = fopen(path, "wb");
    if (!f) { perror("fopen llama2"); return 1; }
    int32_t cfg[7] = { 256, 768, 6, 8, 8, 1024, 256 };
    fwrite(cfg, sizeof(int32_t), 7, f);

    int dim = cfg[0], hidden = cfg[1], layers = cfg[2], vocab = cfg[5];
    size_t total_floats =
        (size_t)vocab * dim +                /* token_embedding_table */
        (size_t)layers * dim +               /* rms_att_weight */
        (size_t)layers * dim * dim +         /* wq */
        (size_t)layers * dim * dim +         /* wk */
        (size_t)layers * dim * dim +         /* wv */
        (size_t)layers * dim * dim +         /* wo */
        (size_t)layers * dim +               /* rms_ffn_weight */
        (size_t)layers * hidden * dim +      /* w1 */
        (size_t)layers * dim * hidden +      /* w2 */
        (size_t)layers * hidden * dim +      /* w3 */
        (size_t)dim;                         /* rms_final_weight */

    float *w = (float *)malloc(total_floats * sizeof(float));
    if (!w) { fprintf(stderr, "oom\n"); fclose(f); return 1; }
    uint64_t rng = 0x11a3a2c000000001ULL;
    size_t off = 0;

    /* token_embedding_table */
    for (size_t i = 0; i < (size_t)vocab * dim; i++) w[off++] = rng_f32(&rng, -0.15f, 0.15f);
    /* rms_att_weight */
    for (size_t i = 0; i < (size_t)layers * dim; i++) w[off++] = rng_f32(&rng, 0.90f, 1.10f);
    /* wq, wk, wv, wo */
    for (size_t i = 0; i < (size_t)4 * layers * dim * dim; i++) w[off++] = rng_f32(&rng, -0.06f, 0.06f);
    /* rms_ffn_weight */
    for (size_t i = 0; i < (size_t)layers * dim; i++) w[off++] = rng_f32(&rng, 0.90f, 1.10f);
    /* w1, w2, w3 */
    for (size_t i = 0; i < (size_t)3 * layers * hidden * dim; i++) w[off++] = rng_f32(&rng, -0.05f, 0.05f);
    /* rms_final_weight */
    for (size_t i = 0; i < (size_t)dim; i++) w[off++] = rng_f32(&rng, 0.90f, 1.10f);

    fwrite(w, sizeof(float), total_floats, f);
    free(w);
    fclose(f);
    return 0;
}

static int gen_lz4_corpus(const char *path, int size_mb) {
    FILE *f = fopen(path, "wb");
    if (!f) { perror("fopen lz4"); return 1; }
    size_t target = (size_t)size_mb * 1024ULL * 1024ULL;
    static const char *SNIPPETS[8] = {
        "{\"ts\":\"2026-12-16T15:00:00Z\",\"svc\":\"arvel-kv\",\"level\":\"INFO\",\"req_id\":",
        ",\"method\":\"PUT\",\"path\":\"/kv/session_alpha\",\"status\":200,\"lat_us\":",
        "}\nimpl module arvel::core::arena;\npub fn insert_node(inout a: Arena[Node], let id: i64) -> Handle[Node] {\n    return a.insert(sink Node.{ id: id, weight: id * 3 + 7 });\n}\n",
        "    if cur_gen == expected_gen && idx < len {\n        acc = (acc +% val) ^ (acc >> 3);\n    } else {\n        return Err(ArenaError::StaleHandle);\n    }\n",
        "GET /kv/user_profile_42 HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nConnection: keep-alive\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 38\r\n\r\n{\"ok\":true,\"value\":\"cached_payload_01\"}\n",
        "// Leaf compilation invariant INV-05: body edits never invalidate downstream ModuleApiHash\n",
        "freeze (graph as ro) {\n    task.scope(s) {\n        s.spawn(fn() { walk(let ro, let root); });\n    }\n}\n"
    };
    uint64_t rng = 0x1240000020260001ULL;
    static char buf[1 << 20];
    size_t written = 0, pos = 0;
    uint64_t seq = 0;
    while (written + pos < target) {
        int s = (int)(rng_next(&rng) & 7);
        const char *p = SNIPPETS[s];
        size_t len = strlen(p);
        if (pos + len + 32 >= sizeof(buf)) {
            size_t rem = target - written;
            size_t n = pos < rem ? pos : rem;
            fwrite(buf, 1, n, f);
            written += n;
            pos = 0;
            if (written >= target) break;
        }
        memcpy(buf + pos, p, len);
        pos += len;
        if (s == 0 || s == 1) {
            int n = snprintf(buf + pos, 24, "%llu", (unsigned long long)(seq++ * 17 + (rng_next(&rng) & 1023)));
            if (n > 0) pos += (size_t)n;
        }
    }
    if (pos > 0 && written < target) {
        size_t rem = target - written;
        fwrite(buf, 1, pos < rem ? pos : rem, f);
    }
    fclose(f);
    return 0;
}

static int gen_nativejson_corpora(const char *dir) {
    char p[1024];
    /* 1. twitter.json (~630 KB): nested tweet objects, escaped strings, metadata */
    snprintf(p, sizeof(p), "%s/twitter.json", dir);
    FILE *f = fopen(p, "wb");
    if (!f) { perror("fopen twitter.json"); return 1; }
    fprintf(f, "{\"statuses\":[");
    for (int i = 0; i < 1600; i++) {
        if (i > 0) fputc(',', f);
        fprintf(f,
            "{\"id\":%lld,\"text\":\"ARVEL tweet #%d with \\\"quotes\\\" and \\nnewline \\u0041\","
            "\"truncated\":%s,\"in_reply_to\":%s,\"retweet_count\":%d,\"favorite_count\":%d,"
            "\"user\":{\"id\":%d,\"screen_name\":\"dev_%d\",\"verified\":%s,\"followers_count\":%d},"
            "\"entities\":{\"hashtags\":[{\"text\":\"arvel\",\"indices\":[0,5]},{\"text\":\"systems\",\"indices\":[6,13]}]}}",
            140000000000LL + (long long)i * 97LL, i,
            (i & 1) ? "true" : "false",
            (i % 3 == 0) ? "null" : "42",
            (i * 13) % 500, (i * 29) % 1200,
            1000 + i, i % 97, (i % 5 == 0) ? "true" : "false", (i * 101) % 50000);
    }
    fprintf(f, "],\"search_metadata\":{\"completed_in\":0.087,\"count\":1600}}\n");
    fclose(f);

    /* 2. citm_catalog.json (~1.7 MB): deeply nested event/seat maps & integer ID arrays */
    snprintf(p, sizeof(p), "%s/citm_catalog.json", dir);
    f = fopen(p, "wb");
    if (!f) { perror("fopen citm_catalog.json"); return 1; }
    fprintf(f, "{\"areaNames\":{\"205706005\":\"Balcony\",\"205706006\":\"Orchestra\"},\"events\":{");
    for (int i = 0; i < 650; i++) {
        if (i > 0) fputc(',', f);
        fprintf(f, "\"%d\":{\"id\":%d,\"name\":\"Concert Hall Session %d\",\"subTopicIds\":[%d,%d,%d],\"logo\":null}",
                300000 + i, 300000 + i, i, 10 + (i % 20), 30 + (i % 40), 70 + (i % 50));
    }
    fprintf(f, "},\"performances\":[");
    for (int i = 0; i < 1900; i++) {
        if (i > 0) fputc(',', f);
        fprintf(f,
            "{\"eventId\":%d,\"id\":%d,\"prices\":[{\"amount\":%d,\"audienceSubCategoryId\":337100890,\"seatCategoryId\":%d}],"
            "\"seatCategories\":[{\"areas\":[{\"areaId\":205706005,\"blockIds\":[%d,%d,%d,%d,%d,%d]}],\"seatCategoryId\":%d}],"
            "\"start\":%lld,\"venueCode\":\"CH_%d\"}",
            300000 + (i % 650), 800000 + i, 2500 + (i % 9) * 500, 338937295 + (i % 4),
            i, i + 1, i + 2, i + 3, i + 4, i + 5, 338937295 + (i % 4),
            1382187600000LL + (long long)i * 3600000LL, i % 16);
    }
    fprintf(f, "]}\n");
    fclose(f);

    /* 3. canada.json (~2.2 MB): dense floating-point GeoJSON polygon coordinate arrays */
    snprintf(p, sizeof(p), "%s/canada.json", dir);
    f = fopen(p, "wb");
    if (!f) { perror("fopen canada.json"); return 1; }
    fprintf(f, "{\"type\":\"FeatureCollection\",\"features\":[{\"type\":\"Feature\",\"properties\":{\"name\":\"Canada\"},\"geometry\":{\"type\":\"Polygon\",\"coordinates\":[");
    for (int ring = 0; ring < 120; ring++) {
        if (ring > 0) fputc(',', f);
        fputc('[', f);
        for (int pt = 0; pt < 760; pt++) {
            if (pt > 0) fputc(',', f);
            double lon = -140.0 + ((ring * 760 + pt) % 8500) * 0.0103125;
            double lat = 42.0 + ((ring * 131 + pt * 17) % 4100) * 0.010125;
            fprintf(f, "[%.6f,%.6f]", lon, lat);
        }
        fputc(']', f);
    }
    fprintf(f, "]}}]}\n");
    fclose(f);
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: gen_data --1brc <out> <rows> | --llama2 <out> | --lz4 <out> <size_mb> | --nativejson <dir>\n");
        return 1;
    }
    if (strcmp(argv[1], "--1brc") == 0 && argc >= 4) {
        return gen_1brc(argv[2], atoll(argv[3]));
    }
    if (strcmp(argv[1], "--llama2") == 0) {
        return gen_llama2(argv[2]);
    }
    if (strcmp(argv[1], "--lz4") == 0 && argc >= 4) {
        return gen_lz4_corpus(argv[2], atoi(argv[3]));
    }
    if (strcmp(argv[1], "--nativejson") == 0) {
        return gen_nativejson_corpora(argv[2]);
    }
    fprintf(stderr, "unknown mode: %s\n", argv[1]);
    return 1;
}
