# arm: real
# about: input redirection from a missing file, through every redirect owner
# gnu-source: redir.c:135 redirection_error (default arm: internal_error "%s: %s" filename strerror)
# needs: ok
read -r line < missing.txt; echo "read=$?"
{ echo inner; } < missing.txt; echo "group=$?"
exec 3< missing.txt; echo "exec=$?"
./ok /d /c exit 0 < missing.txt; echo "external=$?"
mapfile -t arr < missing.txt; echo "mapfile=$? n=${#arr[@]}"
