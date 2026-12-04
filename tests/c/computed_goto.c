#include <stdio.h>
/* a tiny bytecode interpreter dispatched with computed goto (GCC labels as values) */
enum { PUSH, ADD, MUL, DUP, SWAP, JNZ, DEC, PRINT, HALT };
static int run(const int *code) {
    static const void *const table[] = {&&op_push, &&op_add, &&op_mul, &&op_dup, &&op_swap, &&op_jnz, &&op_dec, &&op_print, &&op_halt};
    int stack[64], sp = 0, pc = 0, steps = 0;
#define NEXT goto *table[code[pc++]]
    NEXT;
op_push: stack[sp++] = code[pc++]; steps++; NEXT;
op_add: sp--; stack[sp - 1] += stack[sp]; steps++; NEXT;
op_mul: sp--; stack[sp - 1] *= stack[sp]; steps++; NEXT;
op_dup: stack[sp] = stack[sp - 1]; sp++; steps++; NEXT;
op_swap: { int t = stack[sp - 1]; stack[sp - 1] = stack[sp - 2]; stack[sp - 2] = t; } steps++; NEXT;
op_jnz: { int target = code[pc++]; if (stack[sp - 1]) pc = target; } steps++; NEXT;
op_dec: stack[sp - 1]--; steps++; NEXT;
op_print: printf("top=%d sp=%d\n", stack[sp - 1], sp); steps++; NEXT;
op_halt: return steps;
#undef NEXT
}
static int pick(int k) {
    void *where = k == 0 ? &&zero : k == 1 ? &&one : &&many;
    goto *where;
zero: return 100;
one: return 200;
many: return 300 + k;
}
int main(void) {
    /* acc = 1; n = 10; do { acc *= 2; n--; } while (n) */
    const int prog[] = {PUSH, 1, PUSH, 10, SWAP, PUSH, 2, MUL, SWAP, DEC, JNZ, 4, PRINT, SWAP, PRINT, HALT};
    printf("steps=%d\n", run(prog));
    for (int k = 0; k < 4; k++) printf("pick(%d)=%d\n", k, pick(k));
    return 0;
}
