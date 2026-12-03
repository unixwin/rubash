# arm: real
# about: EACCES opening an unwritable file for output (the unwritable-target face of arm 4)
# gnu-source: redir.c:135 redirection_error (default arm); GNU runs as nobody against a root-owned 0644 file
# needs: ok ro.txt
# gnu-user: nobody
echo x > ro.txt; echo "trunc=$?"
echo x >> ro.txt; echo "append=$?"
exec 3> ro.txt; echo "exec=$?"
{ echo inner; } > ro.txt; echo "group=$?"
exec 4<> ro.txt; echo "rw=$?"
./ok /d /c exit 0 > ro.txt; echo "external=$?"
read -r v < ro.txt; echo "read=$? v=$v"
