# README demo. Render from the repository's root with: vhs demo/demo.tape
# Records whichever `ctrlrsearch` is on your PATH.

Output demo/demo.gif
Require ctrlrsearch
Require sqlite3

# Look: change these and render again.
Set Shell zsh
Set Theme "Catppuccin Mocha"
Set FontSize 16
Set Width 940
Set Height 560
Set Padding 24
Set WindowBar Colorful
Set WindowBarSize 40
Set BorderRadius 10
Set Margin 20
Set MarginFill "#ffffff"
Set TypingSpeed 60ms

# The demo works in a throwaway home directory with a made-up history, never
# on the real one: see demo/setup.zsh.
Hide
Type "source demo/setup.zsh" Enter
Sleep 1s
Show
Sleep 500ms

# Ctrl-R: literal matches first
Ctrl+R
Sleep 1.8s
Type "kube" Sleep 1.5s
Backspace 4 Sleep 400ms
# ...and fuzzy ones when nothing matches as written
Type "dkr up" Sleep 1.8s
# Tab puts the command on the prompt, to edit it
Tab
Sleep 1.2s
Type " --build" Sleep 800ms
Ctrl+U
Sleep 500ms

# Enter runs it
Ctrl+R
Sleep 600ms
Type "date" Sleep 1.2s
Enter
Sleep 1.8s

# Arrow-up: this terminal's commands first, then everything else
Up Sleep 1.2s
Up Sleep 500ms
Up Sleep 500ms
Up Sleep 900ms
Down Sleep 300ms
Down Sleep 300ms
Down Sleep 500ms
# Arrow-down from the newest entry: back on the prompt
Down Sleep 1.2s

# Ctrl-R again narrows to this directory, then to this session
Ctrl+R Sleep 1s
Ctrl+R Sleep 1.8s
Ctrl+R Sleep 1.8s
Escape
Sleep 1s

# The leading space keeps the clean-up itself out of the history, which it
# is about to delete.
Hide
Type " cd / && rm -rf /tmp/ctrlrsearch-demo" Enter
Sleep 500ms
