/* AUM OS — glibc 2.38 compatibility shim for the bundled QEMU test host.
 *
 * The QEMU test host used by CI/agents in this sandbox is a portable build that
 * links against glibc 2.38. Host Debian 12 provides glibc 2.36, which lacks the
 * C23 <stdlib.h>/<stdio.h> entry points and the BSD strlcpy/strlcat. Those are
 * trivial wrappers, so AUM OS ships this shim (loaded with LD_PRELOAD) instead
 * of replacing the host C library.
 *
 * This file is build tooling only: no AUM OS code links against it.
 */
#define _GNU_SOURCE
#include <inttypes.h>
#include <locale.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

long __isoc23_strtol(const char *n, char **e, int b) { return strtol(n, e, b); }
long long __isoc23_strtoll(const char *n, char **e, int b) { return strtoll(n, e, b); }
unsigned long __isoc23_strtoul(const char *n, char **e, int b) { return strtoul(n, e, b); }
unsigned long long __isoc23_strtoull(const char *n, char **e, int b) { return strtoull(n, e, b); }
intmax_t __isoc23_strtoimax(const char *n, char **e, int b) { return strtoimax(n, e, b); }
uintmax_t __isoc23_strtoumax(const char *n, char **e, int b) { return strtoumax(n, e, b); }

long __isoc23_strtol_l(const char *n, char **e, int b, locale_t l) { return strtol_l(n, e, b, l); }
long long __isoc23_strtoll_l(const char *n, char **e, int b, locale_t l) { return strtoll_l(n, e, b, l); }
unsigned long __isoc23_strtoul_l(const char *n, char **e, int b, locale_t l) { return strtoul_l(n, e, b, l); }
unsigned long long __isoc23_strtoull_l(const char *n, char **e, int b, locale_t l) { return strtoull_l(n, e, b, l); }

int __isoc23_sscanf(const char *s, const char *f, ...) {
    va_list a; va_start(a, f); int r = vsscanf(s, f, a); va_end(a); return r;
}
int __isoc23_fscanf(FILE *st, const char *f, ...) {
    va_list a; va_start(a, f); int r = vfscanf(st, f, a); va_end(a); return r;
}
int __isoc23_vsscanf(const char *s, const char *f, va_list a) { return vsscanf(s, f, a); }
int __isoc23_vfscanf(FILE *st, const char *f, va_list a) { return vfscanf(st, f, a); }

size_t strlcpy(char *dst, const char *src, size_t n) {
    size_t len = strlen(src);
    if (n) {
        size_t copy = len >= n ? n - 1 : len;
        memcpy(dst, src, copy);
        dst[copy] = 0;
    }
    return len;
}

size_t strlcat(char *dst, const char *src, size_t n) {
    size_t dlen = strnlen(dst, n);
    if (dlen == n) return n + strlen(src);
    return dlen + strlcpy(dst + dlen, src, n - dlen);
}
