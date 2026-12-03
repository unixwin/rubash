# arm: spawn
# about: the kernel refuses an executable with ENOENT (missing loader) between two good spawns
# gnu-source: execute_cmd.c:6143 (ENOENT -> EX_NOTFOUND), execute_cmd.c:6190-6193 internal_error "cannot execute: required file not found"
# plan: spawn:noloader=ENOENT
# needs: ok noloader
./ok /d /c exit 0; echo "a=$?"
./noloader /d /c exit 0; echo "b=$?"
./ok /d /c exit 0; echo "c=$?"
