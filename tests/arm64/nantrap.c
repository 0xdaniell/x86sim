// tests/arm64/nantrap.c: the NaNs of ARM's arithmetic (translated code has them from a signal handler of libarm64jit's, signals.cpp) wherever a signal
// could get in the way: with every signal blocked, on new threads and GCD's, in handlers, after the program took SIGFPE and SIGTRAP for itself or gave
// them back, in a fork child, under a timer signal; and SIGFPE and SIGTRAP themselves still do what they do on XNU.
// Exit status: the number of lines that differ (each is printed).
#include <dispatch/dispatch.h>
#include <fenv.h>
#include <math.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <unistd.h>

static _Atomic int bad;
static void check(int ok, const char *where, const char *what) { if (!ok) { printf("BAD %s: %s\n", where, what); fflush(stdout); bad++; } }
static uint64_t bits(double d) { uint64_t u; memcpy(&u, &d, 8); return u; }
static uint32_t bitsf(float f) { uint32_t u; memcpy(&u, &f, 4); return u; }
static double of(uint64_t u) { double d; memcpy(&d, &u, 8); return d; }

static void nans(const char *where) {
    volatile double zero = 0, inf = INFINITY, one = 1; volatile float zerof = 0;
    volatile double quiet = of(0x7ff8000000005678), signalling = of(0xfff0000000001234);
    check(bits(zero / zero) == 0x7ff8000000000000, where, "0 / 0");
    check(bits(inf - inf) == 0x7ff8000000000000, where, "inf - inf");
    check(bits(__builtin_sqrt(-one)) == 0x7ff8000000000000, where, "sqrt(-1)");
    check(bitsf(zerof / zerof) == 0x7fc00000, where, "0 / 0 of floats");
    check(bits(quiet + signalling) == 0xfff8000000001234, where, "quiet + signalling");
    check(bits(quiet * one) == 0x7ff8000000005678, where, "quiet * 1");
    typedef double d2 __attribute__((vector_size(16))); volatile d2 a = {0, 6}, b = {0, 2}; d2 q = a / b;
    check(bits(q[0]) == 0x7ff8000000000000 && q[1] == 3, where, "a vector's lane");
    check(!(quiet < one) && !(quiet >= one) && quiet != quiet, where, "compares");
    volatile double big = -1e300; check((int)big == INT32_MIN && (int64_t)big == INT64_MIN, where, "conversions");
}
static void *thread(void *name) { nans(name); return 0; }

static volatile sig_atomic_t got[32];
static void count(int sig) { got[sig]++; }
static void count_nans(int sig) { nans("in a handler"); got[sig]++; }
static void set(int sig, void (*h)(int)) { struct sigaction sa = {0}; sa.sa_handler = h; sigfillset(&sa.sa_mask); sigaction(sig, &sa, 0); }
static int child(int sig, int trap) {  // the signal that ends it
    pid_t p = fork();
    if (!p) { nans("in a fork child"); if (trap) __builtin_debugtrap(); raise(sig); _exit(bad != 0); }
    int st = 0; waitpid(p, &st, 0); return WIFSIGNALED(st) ? WTERMSIG(st) : -WEXITSTATUS(st);
}

int main(void) {
    nans("at first");
    feclearexcept(FE_ALL_EXCEPT); volatile double zero = 0, r = zero / zero; (void)r;
    check(fetestexcept(FE_INVALID) != 0, "fenv", "FE_INVALID");
    check(child(SIGFPE, 0) == SIGFPE, "default action", "SIGFPE");
    check(child(SIGTRAP, 1) == SIGTRAP, "default action", "brk");

    sigset_t all, old, now; sigfillset(&all);
    pthread_sigmask(SIG_SETMASK, &all, &old); nans("all signals blocked");
    pthread_sigmask(SIG_SETMASK, 0, &now); check(sigismember(&now, SIGFPE) && sigismember(&now, SIGTRAP), "all signals blocked", "the mask");
    pthread_t t[8]; for (int i = 0; i < 8; i++) pthread_create(&t[i], 0, thread, "a thread with all blocked"); for (int i = 0; i < 8; i++) pthread_join(t[i], 0);
    pthread_sigmask(SIG_SETMASK, &old, 0);
    dispatch_apply(16, dispatch_get_global_queue(0, 0), ^(size_t i) { (void)i; nans("a GCD worker"); });

    for (int k = 0; k < 2; k++) {
        const int sig = k ? SIGTRAP : SIGFPE;
        set(sig, count); nans("with a handler"); check(got[sig] == 0, "with a handler", "called for a NaN");
        raise(sig); check(got[sig] == 1, "with a handler", "raise"); nans("after its handler ran");
        set(sig, SIG_IGN); raise(sig); nans("ignored"); set(sig, SIG_DFL); nans("given back");
    }
    set(SIGFPE, count_nans); raise(SIGFPE); check(got[SIGFPE] == 2, "a handler of SIGFPE", "raise"); set(SIGFPE, SIG_DFL);
    set(SIGUSR1, count_nans); raise(SIGUSR1); check(got[SIGUSR1] == 1, "in a handler", "raise");

    set(SIGALRM, count_nans); struct itimerval every = {{0, 700}, {0, 700}}, never = {{0, 0}, {0, 0}}; setitimer(ITIMER_REAL, &every, 0);
    for (int i = 0; i < 3000 || (got[SIGALRM] < 20 && i < 10000000); i++) nans("under a timer");
    setitimer(ITIMER_REAL, &never, 0); check(got[SIGALRM] > 0, "under a timer", "no signal came");

    char s[64]; volatile double nan = zero / zero; snprintf(s, sizeof s, "%f %g %d", nan, pow(-8, 1 / 3.0 + zero), isnan(strtod("nan", 0)) != 0);
    check(!strcmp(s, "nan nan 1"), "libm and printf", s); nans("at last");
    printf("%d BAD, %d timer signals\n", bad, (int)got[SIGALRM]); return bad;
}
