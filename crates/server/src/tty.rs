//! Passwords typed at the terminal, for the command line: the prompt on
//! the terminal, what is typed not echoed.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};

use rustix::termios::{self, LocalModes, OptionalActions, Termios};

/// Writes `prompt` to the controlling terminal and reads a line from it
/// with echo off, without its line ending.
pub fn prompt_password(prompt: &str) -> io::Result<String> {
    let tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
    read_hidden(&tty, prompt)
}

/// [`prompt_password`] on `tty`. Its settings come back however reading
/// ends, an error or a panic included.
fn read_hidden(tty: &File, prompt: &str) -> io::Result<String> {
    let mut out = tty;
    out.write_all(prompt.as_bytes())?;
    out.flush()?;
    let saved = termios::tcgetattr(tty)?;
    let mut hidden = saved.clone();
    hidden.local_modes.remove(LocalModes::ECHO);
    // The newline that ends the password still shows.
    hidden.local_modes.insert(LocalModes::ECHONL);
    termios::tcsetattr(tty, OptionalActions::Now, &hidden)?;
    let _restore = Restore { tty, saved };
    let mut line = String::new();
    BufReader::new(tty).read_line(&mut line)?;
    if line.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "no password: the terminal closed",
        ));
    }
    let len = line.trim_end_matches(['\r', '\n']).len();
    line.truncate(len);
    Ok(line)
}

/// Puts back the terminal settings it holds when dropped.
struct Restore<'a> {
    tty: &'a File,
    saved: Termios,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        if let Err(error) = termios::tcsetattr(self.tty, OptionalActions::Now, &self.saved) {
            tracing::warn!(%error, "cannot restore the terminal's echo");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::thread;

    use rustix::fs::{fcntl_setfl, OFlags};
    use rustix::pty::{grantpt, openpt, ptsname, unlockpt, OpenptFlags};

    use super::*;

    /// A pseudo-terminal: its controlling side and the terminal itself.
    fn pty() -> (File, File) {
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).expect("openpt");
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let terminal = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(OFlags::NOCTTY.bits() as i32)
            .open(OsStr::from_bytes(name.as_bytes()))
            .unwrap();
        (File::from(master), terminal)
    }

    /// Types `keys` on the terminal once its echo is off.
    fn type_hidden(master: &File, terminal: &File, keys: &'static [u8]) -> thread::JoinHandle<()> {
        let (master, terminal) = (master.try_clone().unwrap(), terminal.try_clone().unwrap());
        thread::spawn(move || {
            while termios::tcgetattr(&terminal)
                .unwrap()
                .local_modes
                .contains(LocalModes::ECHO)
            {
                thread::yield_now();
            }
            (&master).write_all(keys).unwrap();
        })
    }

    /// What the terminal has shown so far.
    fn shown(master: &File) -> String {
        fcntl_setfl(master, OFlags::NONBLOCK).unwrap();
        let mut shown = Vec::new();
        let mut buf = [0u8; 256];
        while let Ok(n @ 1..) = rustix::io::read(master, &mut buf) {
            shown.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&shown).into_owned()
    }

    #[test]
    fn reads_without_echo_and_restores_the_terminal() {
        let (master, terminal) = pty();
        let before = termios::tcgetattr(&terminal).unwrap();
        assert!(before.local_modes.contains(LocalModes::ECHO));

        let typing = type_hidden(&master, &terminal, b"hunter2 x\n");
        let password = read_hidden(&terminal, "Password: ").unwrap();
        typing.join().unwrap();

        assert_eq!(password, "hunter2 x");
        let screen = shown(&master);
        assert!(screen.starts_with("Password: "), "{screen:?}");
        assert!(!screen.contains("hunter2"), "echoed: {screen:?}");
        let after = termios::tcgetattr(&terminal).unwrap();
        assert_eq!(after.local_modes, before.local_modes);
    }

    #[test]
    fn restores_the_terminal_when_reading_fails() {
        let (master, terminal) = pty();
        let before = termios::tcgetattr(&terminal).unwrap();

        // Ctrl-D at the start of a line: the end of input.
        let typing = type_hidden(&master, &terminal, b"\x04");
        let error = read_hidden(&terminal, "Password: ").unwrap_err();
        typing.join().unwrap();

        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        let after = termios::tcgetattr(&terminal).unwrap();
        assert_eq!(after.local_modes, before.local_modes);
    }
}
