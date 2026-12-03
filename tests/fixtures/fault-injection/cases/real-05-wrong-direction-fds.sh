# arm: real
# about: writing to a read-only descriptor and reading from a write-only one (EBADF)
# gnu-source: builtins/common.c:319 sh_chkwrite -> sh_wrerror; builtins/read.def read error
printf 'a\n' > f
exec 3< f; echo x >&3; echo "write_ro=$?"
exec 4> g; read -r v <&4; echo "read_wo=$?"
