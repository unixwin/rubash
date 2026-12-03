# arm: spawn
# about: an ENOENT exec refusal inside a command substitution, an if condition and an || list
# gnu-source: execute_cmd.c:6143 / 6193 shell_execve; subst.c:7143 command_substitute
# plan: spawn:noloader=ENOENT
# needs: noloader
v=$(./noloader /d /c exit 0); echo "comsub=$? v=[$v]"
if ./noloader /d /c exit 0; then echo then; else echo "else=$?"; fi
./noloader /d /c exit 0 || echo "or=$?"
