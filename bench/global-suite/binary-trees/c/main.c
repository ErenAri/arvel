#include <stdio.h>
#include <stdlib.h>

typedef struct Node {
    struct Node *left;
    struct Node *right;
} Node;

static Node *make_tree(int depth) {
    Node *n = (Node *)malloc(sizeof(Node));
    if (depth > 0) {
        n->left = make_tree(depth - 1);
        n->right = make_tree(depth - 1);
    } else {
        n->left = NULL;
        n->right = NULL;
    }
    return n;
}

static long long check_tree(const Node *n) {
    if (!n->left) return 1;
    return 1 + check_tree(n->left) + check_tree(n->right);
}

static void free_tree(Node *n) {
    if (n->left) {
        free_tree(n->left);
        free_tree(n->right);
    }
    free(n);
}

int main(int argc, char **argv) {
    int n = 19;
    const char *env = getenv("GLOBAL_BT_N");
    if (argc > 1) n = atoi(argv[1]);
    else if (env && *env) n = atoi(env);

    int min_depth = 4;
    int max_depth = (min_depth + 2 > n) ? (min_depth + 2) : n;
    int stretch_depth = max_depth + 1;

    Node *stretch = make_tree(stretch_depth);
    printf("stretch tree of depth %d\t check: %lld\n", stretch_depth, check_tree(stretch));
    free_tree(stretch);

    Node *long_lived = make_tree(max_depth);

    for (int depth = min_depth; depth <= max_depth; depth += 2) {
        int iterations = 1 << (max_depth - depth + min_depth);
        long long check = 0;
        for (int i = 0; i < iterations; i++) {
            Node *t = make_tree(depth);
            check += check_tree(t);
            free_tree(t);
        }
        printf("%d\t trees of depth %d\t check: %lld\n", iterations, depth, check);
    }

    printf("long lived tree of depth %d\t check: %lld\n", max_depth, check_tree(long_lived));
    free_tree(long_lived);
    return 0;
}
