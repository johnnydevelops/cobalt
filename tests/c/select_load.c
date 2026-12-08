/* Loads through a pointer chosen by a select whose other arm is not an address: fontconfig's
 * members hold a pointer or a tagged offset (FcPointerMember), and only the chosen one may be
 * read. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

struct node {
    int value; /* (first: the load through the select is at offset 0) */
    struct node *next; /* a pointer, or (odd) an offset from this node */
};

#define IS_OFFSET(p) ((((intptr_t)(p)) & 1) != 0)
#define OFFSET_TO_PTR(b, o, t) ((t *)((intptr_t)(b) + ((o) & ~1)))
#define MEMBER(s, m, t) (IS_OFFSET((s)->m) ? OFFSET_TO_PTR(s, (intptr_t)(s)->m, t) : (s)->m)

/* many values live across the load (as in a large function): the emitter then gives every
 * value its own local, evaluated where it is defined, rather than folding the loads into the
 * select (an `if` expression, which would evaluate only the chosen one) */
volatile int vals[140];
#define T(i) int v##i = vals[i];
#define T10(i) T(i##0) T(i##1) T(i##2) T(i##3) T(i##4) T(i##5) T(i##6) T(i##7) T(i##8) T(i##9)
#define S(i) v##i *(i % 7 + 1) +
#define S10(i) S(i##0) S(i##1) S(i##2) S(i##3) S(i##4) S(i##5) S(i##6) S(i##7) S(i##8) S(i##9)

__attribute__((noinline)) static int next_value(struct node *n) {
    T10(1) T10(2) T10(3) T10(4) T10(5) T10(6) T10(7) T10(8) T10(9) T10(10) T10(11) T10(12) T10(13)
    int r = MEMBER(n, next, struct node)->value;
    vals[0] = r;
    return S10(1) S10(2) S10(3) S10(4) S10(5) S10(6) S10(7) S10(8) S10(9) S10(10) S10(11) S10(12) S10(13) r;
}

__attribute__((noinline)) static int sum(struct node *n) {
    int s = 0;
    while (n) {
        s += n->value;
        n = MEMBER(n, next, struct node);
    }
    return s;
}

int main(void) {
    /* nodes high up: for a plain pointer, the offset arm (node + pointer) is past memory */
    char *pad = malloc(32 << 20);
    struct node *nodes = malloc(5 * sizeof *nodes);
    if (!pad || !nodes) return 1;
    pad[0] = 1;
    for (int i = 0; i < 5; i++) nodes[i].value = (i + 1) * 10;
    for (int i = 0; i < 140; i++) vals[i] = i;
    nodes[0].next = &nodes[1];
    nodes[1].next = &nodes[2];
    nodes[2].next = (struct node *)(sizeof(struct node) | 1); /* an offset, to nodes[3] */
    nodes[3].next = 0;
    /* a backward offset: as a pointer, that odd number is near the top of the address space */
    nodes[4].next = (struct node *)((((intptr_t)&nodes[0] - (intptr_t)&nodes[4])) | 1);
    printf("%d\n", sum(&nodes[0]));
    printf("%d %d %d %d\n", next_value(&nodes[0]), next_value(&nodes[1]), next_value(&nodes[2]), next_value(&nodes[4]));
    free(nodes);
    free(pad);
    return 0;
}
