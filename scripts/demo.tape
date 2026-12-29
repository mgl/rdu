# Recorded by scripts/demo.sh, which creates the workspace directory.
Output demo.gif

Set Shell bash
Set FontFamily "JetBrains Mono"
Set FontSize 20
Set LineHeight 1.15
Set Width 1240
Set Height 580
Set Padding 28
Set Framerate 15
Set TypingSpeed 70ms
Set Theme { "name": "rdu", "black": "#1b2230", "red": "#ff6b6b", "green": "#3ecf8e", "yellow": "#f2c14e", "blue": "#6aa9ff", "magenta": "#c792ea", "cyan": "#5cd6e0", "white": "#d5dbe6", "brightBlack": "#5a6579", "brightRed": "#ff8787", "brightGreen": "#63e6a9", "brightYellow": "#ffd77a", "brightBlue": "#8fc0ff", "brightMagenta": "#dbb2f5", "brightCyan": "#86e6ee", "brightWhite": "#f4f6fa", "background": "#0f141d", "foreground": "#d5dbe6", "selection": "#2c3548", "cursor": "#3ecf8e" }
Env PS1 "$ "

Type "rdu workspace"
Sleep 400ms
Enter
Sleep 1800ms
Screenshot browser.png
Sleep 400ms

# Look inside the largest directory, and mark one of its entries.
Right
Sleep 1200ms
Down
Sleep 500ms
Type "d"
Sleep 1200ms
Left
Sleep 900ms

# Mark another directory, then review both. Nothing is deleted.
Down
Sleep 500ms
Type "d"
Sleep 1500ms
Type "x"
Sleep 2800ms
Screenshot review.png
Sleep 400ms
Escape
Sleep 700ms
Type "u"
Sleep 600ms

# Filter by name.
Type "/"
Sleep 400ms
Type "s"
Sleep 1400ms
Escape
Sleep 1200ms
