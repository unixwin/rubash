shopt -s extglob
v=$(case 709 in +([0-9])) printf num ;; *) printf sym ;; esac)
printf '<%s>\n' "$v"
