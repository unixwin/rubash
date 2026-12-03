# arm: real
# about: a directory where a file is expected: output target, read source, command
# gnu-source: redir.c:135 redirection_error; builtins/read.def read error (EISDIR); execute_cmd.c:6144 shell_execve file_isdir
# needs: dir
echo x > d; echo "out=$?"
read -r v < d; echo "read=$?"
./d; echo "exec=$?"
