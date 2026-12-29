"""Drive the interactive browser through a pseudo-terminal."""

import fcntl
import os
import pty
import select
import struct
import termios
import time


class Session:
    """A running `rdu` browser attached to a 120x40 terminal."""

    def __init__(self, command, env=None):
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
        self.initial_mode = termios.tcgetattr(slave)
        self.pid = os.fork()
        if self.pid == 0:
            os.close(self.master)
            os.login_tty(slave)
            os.execvpe(command[0], command, {**os.environ, "TERM": "xterm-256color", **(env or {})})
        # Keeping this end open preserves the terminal mode after rdu exits.
        self.slave = slave
        self.screen = b""

    def send(self, keys):
        os.write(self.master, keys)

    def wait_for(self, marker, timeout=20):
        """Reads the screen until `marker` is drawn, then forgets what was read."""
        deadline = time.monotonic() + timeout
        while marker not in self.screen:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not self._read(remaining):
                raise TimeoutError(f"{marker!r} not drawn; last output: {self.screen[-400:]!r}")
        self.screen = b""

    def _read(self, timeout):
        if not select.select([self.master], [], [], timeout)[0]:
            return False
        self.screen += os.read(self.master, 1 << 16)
        return True

    def finish(self, timeout=20):
        """Waits for exit and returns the exit code."""
        deadline = time.monotonic() + timeout
        while True:
            self._read(0.002)
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.final_mode = termios.tcgetattr(self.slave)
                os.close(self.master)
                os.close(self.slave)
                return os.waitstatus_to_exitcode(status)
            if time.monotonic() > deadline:
                os.kill(self.pid, 9)
                raise TimeoutError("rdu did not exit")
