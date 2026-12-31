shopt -s extglob
parts=(stage9 dry7 '' 'wet 43')
printf '<%s>\n' "${parts[@]%%+([0-9])}"
