// x86Sim: simshim_log.h's functions. simshim_load.c includes this file; a retail device's libsimfeatures, a library of its own,
// has a copy (they are hidden, so that no program finds them).
#include "simshim_log.h"
#include <fcntl.h>
#include <mach-o/dyld.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// simshim_log.h: the translator's log of this process (the file libarm64jit names <exe>.<pid>.log), else stderr
void shim_log(const char* line, size_t n)
{
	const char* dir = getenv("X86SIM_A64_LOG");
	char exe[1024], path[1536];
	uint32_t len = sizeof(exe);
	int fd = -1;
	if (dir && *dir && _NSGetExecutablePath(exe, &len) == 0) {
		static int made;
		if (!made) {
			made = 1;
			mkdir(dir, 0777);
		}
		const char* b = strrchr(exe, '/');
		snprintf(path, sizeof(path), "%s/%s.%d.log", dir, b ? b + 1 : exe, (int) getpid());
		fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0644);
	}
	if (fd < 0) {
		write(2, line, n);
		return;
	}
	write(fd, line, n);
	close(fd);
}

void shim_logf(const char* fmt, ...)
{
	char line[1024];
	va_list ap;
	va_start(ap, fmt);
	int n = vsnprintf(line, sizeof(line), fmt, ap);
	va_end(ap);
	if (n > 0)
		shim_log(line, (size_t) n < sizeof(line) ? (size_t) n : sizeof(line) - 1);
}

// The executable's path when this process is a third-party app or one of its extensions, else NULL: those are the
// code developers test, where x86Sim's per-app parts load; system processes keep Apple's behaviour. Their executables
// are in a container of Bundle/Application: a simulator's data/Containers/..., a real iOS's /private/var/containers/...
const char* shim_app_exe(void)
{
	static char exe[1024];
	static int known; // 1: an app, 2: not
	if (!known) {
		uint32_t n = sizeof exe;
		known = _NSGetExecutablePath(exe, &n) == 0 && strcasestr(exe, "/containers/Bundle/Application/") ? 1 : 2;
	}
	return known == 1 ? exe : NULL;
}
