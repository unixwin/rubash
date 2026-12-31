printf 'a\nb\n' > >(n=0; until ! read -r v; do ((++n)); done; echo "rows=$n")
