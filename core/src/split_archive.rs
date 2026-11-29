//! Shell-compatible framing for ordered multipart archives.

use std::io;

/// Metadata for one ordered archive part.
///
/// ```
/// use sharutils_core::split_archive::Part;
/// let part = Part::new("0123456789abcdef0123456789abcdef", 1, 2, false).unwrap();
/// assert_eq!(part.filename(), "part-0000000000000001");
/// ```
#[derive(Debug)]
pub struct Part {
    id: String,
    number: u64,
    total: u64,
    cut_mark: bool,
}

impl Part {
    /// Validates a hexadecimal archive ID and one-based part numbers.
    ///
    /// Returns an error for malformed IDs or invalid part counts.
    pub fn new(id: &str, number: u64, total: u64, cut_mark: bool) -> io::Result<Self> {
        if id.len() != 32
            || !id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || number == 0
            || number > total
            || total > 1_000_000
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid split archive metadata",
            ));
        }
        Ok(Self {
            id: id.into(),
            number,
            total,
            cut_mark,
        })
    }

    /// Returns the private working-directory name.
    pub fn directory(&self) -> String {
        format!(".rusty-shar-split-{}", self.id)
    }

    /// Returns the current part's fixed-width filename.
    pub fn filename(&self) -> String {
        format!("part-{:016}", self.number)
    }

    /// Returns the part number.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// Returns the total number of parts.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Builds the shell script prefix through the uuencode header.
    pub fn header(&self) -> String {
        let mut output = String::new();
        if self.cut_mark {
            output.push_str("---- Cut Here and feed the following to sh ----\n\n");
        }
        output.push_str(&format!(
            "#!/bin/sh\n# Rusty-shar-part {} {} {}\nset -e\numask 077\nwork='./{}'\n",
            self.id,
            self.number,
            self.total,
            self.directory()
        ));
        if self.number == 1 {
            output.push_str(&format!(
                "mkdir \"$work\"\nprintf '%s\\n' '{}' > \"$work/total\"\n",
                self.total
            ));
        } else {
            output.push_str(&format!(
                "test ! -L \"$work\"\ntest \"$(cat \"$work/total\")\" = '{}'\ntest -f \"$work/part-{:016}\"\n",
                self.total, self.number - 1
            ));
            if self.number == self.total {
                output.push_str(&format!(
                    "i=1\nwhile [ \"$i\" -lt '{}' ]; do\n  test -f \"$work/part-$(printf '%016d' \"$i\")\"\n  i=$((i + 1))\ndone\n",
                    self.total
                ));
            }
        }
        output.push_str(&format!(
            "test ! -e \"$work/{}\"\nuudecode -o \"$work/{}\" <<'SHAR_SPLIT_EOF'\nbegin 600 data\n",
            self.filename(),
            self.filename()
        ));
        output
    }

    /// Builds the shell script suffix following the uuencode trailer.
    pub fn footer(&self) -> String {
        let mut output = String::from("SHAR_SPLIT_EOF\n");
        if self.number == self.total {
            output.push_str(
                "cat \"$work\"/part-* > \"$work/archive\"\nsh \"$work/archive\" \"$@\"\nrm \"$work\"/part-* \"$work/archive\" \"$work/total\"\nrmdir \"$work\"\n",
            );
        }
        output.push_str("exit 0\n");
        output
    }
}
