/*
 * gtaxllte-powerkey: tablet-style power button for the SM-T585.
 * Short press -> "/usr/libexec/gtaxllte-power-action short" (screen off/on)
 * Hold >= 2 s  -> "/usr/libexec/gtaxllte-power-action long"  (shut down)
 * Reads KEY_POWER from the given evdev node (gpio-keys).
 * Freestanding (no libc): raw Linux syscalls only.
 */
#include <linux/input.h>
#include <linux/sched.h>
#include <asm/unistd.h>

#define HOLD_MS 2000
#define SIGCHLD_ 17

static long sys6(long n, long a, long b, long c, long d, long e)
{
	register long x8 asm("x8") = n, x0 asm("x0") = a, x1 asm("x1") = b, x2 asm("x2") = c, x3 asm("x3") = d, x4 asm("x4") = e;
	asm volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4) : "memory");
	return x0;
}
#define sys(n, a, b, c, d) sys6(n, a, b, c, d, 0)

static void __attribute__((noreturn)) die(long code)
{
	sys(__NR_exit, code, 0, 0, 0);
	for (;;);
}

struct pollfd_ { int fd; short events, revents; };
struct ts_ { long s, ns; };

static void run_action(const char *what)
{
	static char *const envp[] = { "PATH=/usr/sbin:/usr/bin:/sbin:/bin", 0 };
	char *argv[] = { "/usr/libexec/gtaxllte-power-action", (char *)what, 0 };
	long pid = sys6(__NR_clone, SIGCHLD_, 0, 0, 0, 0);

	if (pid == 0) {
		sys(__NR_execve, (long)argv[0], (long)argv, (long)envp, 0);
		die(127);
	}
}

static void reap(void)
{
	while (sys6(__NR_wait4, -1, 0, 1 /* WNOHANG */, 0, 0) > 0)
		;
}

void __attribute__((noreturn)) start_c(long *sp)
{
	char **argv = (char **)(sp + 1);
	struct input_event ev[16];
	struct pollfd_ p;
	struct ts_ ts, *tsp;
	int pressed = 0, long_done = 0;
	long fd, n, r;

	if (sp[0] < 2)
		die(2);
	fd = sys(__NR_openat, -100, (long)argv[1], 0, 0);
	if (fd < 0)
		die(3);
	p.fd = fd;
	p.events = 1;	/* POLLIN */

	for (;;) {
		reap();
		if (pressed && !long_done) {
			ts.s = HOLD_MS / 1000;
			ts.ns = (HOLD_MS % 1000) * 1000000L;
			tsp = &ts;
		} else {
			ts.s = 5;	/* wake up periodically to reap children */
			ts.ns = 0;
			tsp = &ts;
		}
		r = sys6(__NR_ppoll, (long)&p, 1, (long)tsp, 0, 0);
		if (r == 0) {
			if (pressed && !long_done) {
				long_done = 1;
				run_action("long");
			}
			continue;
		}
		if (r < 0)
			continue;
		n = sys(__NR_read, fd, (long)ev, sizeof(ev), 0);
		if (n <= 0)
			die(6);
		for (long i = 0; i < n / (long)sizeof(ev[0]); i++) {
			if (ev[i].type != EV_KEY || ev[i].code != KEY_POWER)
				continue;
			if (ev[i].value == 1 && !pressed) {
				pressed = 1;
				long_done = 0;
			} else if (ev[i].value == 0 && pressed) {
				pressed = 0;
				if (!long_done)
					run_action("short");
			}
		}
	}
}

asm(".global _start\n_start:\n mov x0, sp\n b start_c\n");
