/* SQLite (fetched by fetch.sh) on an in-memory database: a workload of inserts, indexes,
 * joins, aggregates, window functions, CTEs, JSON and string functions. Built with
 * SQLITE_OS_OTHER: the VFS below provides randomness and time, and no files. */
#include <stdio.h>
#include <string.h>
#include "sqlite3.h"

static int vfs_open(sqlite3_vfs *v, const char *n, sqlite3_file *f, int fl, int *o) { (void)v; (void)n; (void)f; (void)fl; (void)o; return SQLITE_CANTOPEN; }
static int vfs_delete(sqlite3_vfs *v, const char *n, int s) { (void)v; (void)n; (void)s; return SQLITE_OK; }
static int vfs_access(sqlite3_vfs *v, const char *n, int f, int *r) { (void)v; (void)n; (void)f; *r = 0; return SQLITE_OK; }
static int vfs_fullpath(sqlite3_vfs *v, const char *n, int len, char *out) { (void)v; snprintf(out, (size_t)len, "%s", n); return SQLITE_OK; }
static int vfs_random(sqlite3_vfs *v, int n, char *out) {
    /* deterministic, so native and Luau builds agree */
    static unsigned x = 12345;
    (void)v;
    for (int i = 0; i < n; i++) { x = x * 1103515245u + 12345u; out[i] = (char)(x >> 16); }
    return n;
}
static int vfs_sleep(sqlite3_vfs *v, int us) { (void)v; return us; }
static int vfs_time(sqlite3_vfs *v, double *t) { (void)v; *t = 2460000.5; return SQLITE_OK; }
static int vfs_error(sqlite3_vfs *v, int n, char *s) { (void)v; if (n) s[0] = 0; return 0; }
static sqlite3_vfs mem_vfs = {1, 0, 512, 0, "cobalt", 0, vfs_open, vfs_delete, vfs_access, vfs_fullpath,
                              0, 0, 0, 0, vfs_random, vfs_sleep, vfs_time, vfs_error};
int sqlite3_os_init(void) { return sqlite3_vfs_register(&mem_vfs, 1); }
int sqlite3_os_end(void) { return SQLITE_OK; }

static int row(void *label, int n, char **vals, char **cols) {
    (void)cols;
    printf("%s:", (const char *)label);
    for (int i = 0; i < n; i++) printf(" %s", vals[i] ? vals[i] : "NULL");
    printf("\n");
    return 0;
}
static void q(sqlite3 *db, const char *label, const char *sql) {
    char *err = 0;
    if (sqlite3_exec(db, sql, row, (void *)label, &err) != SQLITE_OK) {
        printf("%s: error %s\n", label, err);
        sqlite3_free(err);
    }
}

int main(void) {
    sqlite3 *db;
    if (sqlite3_open(":memory:", &db) != SQLITE_OK) { printf("open failed\n"); return 1; }
    printf("sqlite %s\n", sqlite3_libversion());
    q(db, "schema", "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT, score REAL, grp INT);"
                    "CREATE TABLE g(grp INTEGER PRIMARY KEY, label TEXT);");
    sqlite3_exec(db, "BEGIN", 0, 0, 0);
    sqlite3_stmt *ins;
    sqlite3_prepare_v2(db, "INSERT INTO t(name, score, grp) VALUES (?, ?, ?)", -1, &ins, 0);
    unsigned x = 42;
    for (int i = 0; i < 20000; i++) {
        x = x * 1664525u + 1013904223u;
        char name[32];
        snprintf(name, sizeof name, "item%05u", x % 100000);
        sqlite3_bind_text(ins, 1, name, -1, SQLITE_TRANSIENT);
        sqlite3_bind_double(ins, 2, (x >> 8) % 100000 / 100.0);
        sqlite3_bind_int(ins, 3, (int)(x % 17));
        sqlite3_step(ins);
        sqlite3_reset(ins);
    }
    sqlite3_finalize(ins);
    for (int k = 0; k < 17; k++) {
        char sql[96];
        snprintf(sql, sizeof sql, "INSERT INTO g VALUES (%d, 'group-%c')", k, 'A' + k);
        sqlite3_exec(db, sql, 0, 0, 0);
    }
    sqlite3_exec(db, "COMMIT", 0, 0, 0);
    q(db, "index", "CREATE INDEX t_grp ON t(grp); CREATE INDEX t_score ON t(score);");
    q(db, "count", "SELECT count(*), sum(grp), round(avg(score), 4), min(name), max(name) FROM t");
    q(db, "group", "SELECT t.grp, g.label, count(*), round(sum(score), 2), round(max(score) - min(score), 2) FROM t JOIN g USING(grp) GROUP BY t.grp ORDER BY 3 DESC, 1 LIMIT 5");
    q(db, "top", "SELECT id, name, score FROM t ORDER BY score DESC, id LIMIT 3");
    q(db, "range", "SELECT count(*) FROM t WHERE score BETWEEN 250 AND 260 AND grp IN (1, 3, 5)");
    q(db, "window", "SELECT id, round(sum(score) OVER (ORDER BY id ROWS 3 PRECEDING), 2), rank() OVER (PARTITION BY grp ORDER BY score) FROM t WHERE id % 4000 = 0 ORDER BY id");
    q(db, "cte", "WITH RECURSIVE fib(n, a, b) AS (SELECT 1, 0, 1 UNION ALL SELECT n + 1, b, a + b FROM fib WHERE n < 90) SELECT n, a FROM fib WHERE n IN (10, 50, 90)");
    q(db, "strings", "SELECT upper(name), substr(name, 5, 3), replace(name, 'item', 'x'), length(name), instr(name, '0'), printf('%08.3f|%-6s|%x', score, grp, id) FROM t WHERE id IN (7, 777)");
    q(db, "json", "SELECT json_object('id', id, 'tags', json_array(grp, name)), json_extract('{\"a\":[1,2,{\"b\":3}]}', '$.a[2].b') FROM t WHERE id = 1");
    q(db, "json_agg", "SELECT json_group_array(id) FROM (SELECT id FROM t WHERE grp = 0 ORDER BY id LIMIT 5)");
    q(db, "update", "UPDATE t SET score = score * 2 WHERE grp = 4; DELETE FROM t WHERE grp = 16; SELECT count(*), round(sum(score), 2) FROM t");
    q(db, "having", "SELECT grp, count(*) AS c FROM t GROUP BY grp HAVING c > 1200 ORDER BY grp");
    q(db, "subquery", "SELECT count(*) FROM t WHERE score > (SELECT avg(score) FROM t) AND name LIKE 'item1%'");
    q(db, "math", "SELECT 7 / 2, 7.0 / 2, -7 % 3, 1 << 40, 9223372036854775807 + 0, round(2.5), cast('12abc' AS INT), typeof(1e300 * 10)");
    sqlite3_close(db);
    return 0;
}
