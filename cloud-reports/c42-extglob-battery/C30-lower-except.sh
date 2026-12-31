shopt -s extglob
v=RIVET
printf '<%s>\n' "${v,,!(I|E)}"
