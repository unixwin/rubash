printf '1:oak\n2:elm\n' > >(while IFS=: read -r i t; do echo "$t=$i"; done)
