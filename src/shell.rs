/// POSIX shell-ish helpers mirroring Python's `shlex.split` / `shlex.join`.
pub fn split_command(command: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                has_token = true;
                match chars.next() {
                    Some(next) => current.push(next),
                    None => current.push('\\'),
                }
            }
            '\'' => {
                has_token = true;
                for next in chars.by_ref() {
                    if next == '\'' {
                        break;
                    }
                    current.push(next);
                }
            }
            '"' => {
                has_token = true;
                while let Some(next) = chars.next() {
                    if next == '"' {
                        break;
                    }
                    if next == '\\' {
                        match chars.peek() {
                            Some('"') | Some('\\') | Some('$') | Some('`') => {
                                current.push(chars.next().unwrap());
                                continue;
                            }
                            _ => {}
                        }
                    }
                    current.push(next);
                }
            }
            ' ' | '\t' | '\n' => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            _ => {
                has_token = true;
                current.push(c);
            }
        }
    }

    if has_token {
        tokens.push(current);
    }

    tokens
}

pub fn quote(token: &str) -> String {
    if !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
    {
        return token.to_string();
    }

    format!("'{}'", token.replace('\'', "'\\''"))
}

pub fn join_command<S: AsRef<str>>(args: &[S]) -> String {
    args.iter()
        .map(|arg| quote(arg.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct TerminalArguments {
    pub env_vars: Vec<String>,
    pub executable: String,
    pub arguments: Vec<String>,
}

/// Port of `extract_terminal_arguments` from `lib/utils.py`.
pub fn terminal_arguments(command: &str) -> TerminalArguments {
    let tokens = split_command(command);
    let mut result = TerminalArguments::default();

    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];

        if token == "env" {
            index += 1;
            continue;
        }

        if token.contains('=') && !token.starts_with('/') && !token.starts_with('-') {
            result.env_vars.push(token.clone());
        } else if result.executable.is_empty() && !token.starts_with('-') {
            result.executable = token.clone();
        } else {
            result.arguments.push(token.clone());
        }

        index += 1;
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_commands() {
        assert_eq!(
            split_command("'/tmp/My App.AppImage' --flag 'a b'"),
            vec!["/tmp/My App.AppImage", "--flag", "a b"]
        );
        assert_eq!(
            split_command("/tmp/plain.AppImage --flag"),
            vec!["/tmp/plain.AppImage", "--flag"]
        );
    }

    #[test]
    fn extracts_env_and_arguments() {
        let parsed = terminal_arguments("env DESKTOPINTEGRATION=1 /opt/app.AppImage %U --x");
        assert_eq!(parsed.env_vars, vec!["DESKTOPINTEGRATION=1"]);
        assert_eq!(parsed.executable, "/opt/app.AppImage");
        assert_eq!(parsed.arguments, vec!["%U", "--x"]);
    }

    #[test]
    fn joins_with_quoting() {
        assert_eq!(quote("/opt/foo bar.AppImage"), "'/opt/foo bar.AppImage'");
        assert_eq!(join_command(&["/opt/a", "b c"]), "/opt/a 'b c'");
    }
}
