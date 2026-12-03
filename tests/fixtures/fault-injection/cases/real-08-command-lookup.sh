# arm: real
# about: command lookup failures: not found, a dangling hashed path, a missing slash path
# gnu-source: execute_cmd.c:6126 shell_execve (ENOENT -> EX_NOTFOUND, file_error); findcmd.c search_for_command
no_such_cmd_faultinj; echo "notfound=$?"
hash -p ./nonexistent/prog prog; prog; echo "hashed=$?"
./missing_prog; echo "slash=$?"
