# arm: spawn
# about: an ENOENT exec refusal on either side of a pipeline lands in PIPESTATUS
# gnu-source: execute_cmd.c:6143 / 6193 shell_execve; execute_cmd.c execute_pipeline
# plan: spawn:noloader=ENOENT
# needs: ok noloader
./noloader /d /c exit 0 | ./ok /d /c exit 0; echo "left=${PIPESTATUS[*]}"
./ok /d /c exit 0 | ./noloader /d /c exit 0; echo "right=${PIPESTATUS[*]}"
