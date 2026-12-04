/* Walking an intrusive singly linked list the way the Linux kernel's llist_for_each_entry does:
 * the loop ends when container_of(NULL) is reached, a pointer just below address 0. */
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

struct node { struct node *next; };
struct item { int pad[7]; int value; struct node link; };

#define container_of(p, T, m) ((T *)((char *)(p) - offsetof(T, m)))
#define entry_nonnull(pos, m) ((uintptr_t)(pos) + offsetof(__typeof__(*(pos)), m) != 0)

__attribute__((noinline)) static int sum(struct node *first) {
    int total = 0;
    for (struct item *it = container_of(first, struct item, link); entry_nonnull(it, link);
         it = container_of(it->link.next, struct item, link))
        total += it->value;
    return total;
}

int main(void) {
    struct item c = {{0}, 3, {0}}, b = {{0}, 20, {&c.link}}, a = {{0}, 100, {&b.link}};
    printf("%d %d\n", sum(&a.link), sum(0));
    return 0;
}
