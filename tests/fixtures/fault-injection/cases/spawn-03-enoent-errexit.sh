# arm: spawn
# about: an ENOENT exec refusal under errexit stops the shell with 127
# gnu-source: execute_cmd.c:6143 / 6193 shell_execve; execute_cmd.c:624 execute_command_internal (errexit)
# plan: spawn:noloader=ENOENT
# needs: noloader
set -e
./noloader /d /c exit 0
echo unreached
