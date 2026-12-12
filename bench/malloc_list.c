// linked lists built with malloc and taken apart with free; mixed sizes
#include <cobalt.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
struct node { struct node *next; uint32_t v; char pad[]; };
COBALT_EXPORT(bench) unsigned bench(unsigned n) {
    uint32_t r = 0, s = 12345;
    for (unsigned round = 0; round < n; round++) {
        struct node *head = 0;
        for (int i = 0; i < 1000; i++) {
            s = s * 1103515245u + 12345u;
            struct node *x = malloc(sizeof *x + ((s >> 16) & 63));
            x->v = s;
            x->next = head;
            head = x;
        }
        // free every other node, then reallocate some
        for (struct node *p = head; p && p->next; p = p->next) {
            struct node *d = p->next;
            p->next = d->next;
            r += d->v;
            free(d);
        }
        while (head) {
            struct node *d = head;
            head = head->next;
            r ^= d->v;
            free(d);
        }
    }
    return r;
}
