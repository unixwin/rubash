# arm: real
# about: writes and reads through closed or never-opened descriptors (EBADF)
# gnu-source: builtins/common.c:319 sh_chkwrite -> sh_wrerror; redir.c:149 redirection_error EBADF arm; builtins/read.def read error
echo payload >&-; echo "echo=$?"
printf '%s\n' payload >&-; echo "printf=$?"
echo payload >&7; echo "dup7=$?"
read -r v <&-; echo "read=$?"
exec 3>&-; echo payload >&3; echo "closed3=$?"
mapfile -t arr <&-; echo "mapfile=$? n=${#arr[@]}"
