# vhs script: capture cgfdtop's main table view as a GIF.
#
# Assumes the test VM is reachable via `ssh test` and that cgfdtop +
# the test scripts are at /home/htejun/os/cgfdtop on the VM.
#
# Usage: cd ~/os/cgfdtop && vhs test/screenshot-table.tape
Output images/table.gif
Set Shell bash
Set FontSize 18
Set Width 1600
Set Height 900
Set TypingSpeed 5ms

Type `ssh -tt test bash /home/htejun/os/cgfdtop/test/demo-runner.sh`
Enter
Sleep 12s
Type "f"
Sleep 2s
Screenshot images/table.png
Type "q"
Sleep 1s
