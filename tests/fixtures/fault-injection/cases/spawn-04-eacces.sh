# arm: spawn
# about: the kernel refuses an executable with EACCES: 126 + Permission denied
# gnu-source: execute_cmd.c:6143 (EX_NOEXEC), execute_cmd.c:6150-6153 / 6195-6198 file_error
# plan: spawn:noexec=EACCES
# needs: noexec
./noexec /d /c exit 0; echo "simple=$?"
v=$(./noexec /d /c exit 0); echo "comsub=$? v=[$v]"
