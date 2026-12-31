shopt -u extglob
printf 'before\n'
printf '%s\n' src/!(temp)/*.o
printf 'after\n'
