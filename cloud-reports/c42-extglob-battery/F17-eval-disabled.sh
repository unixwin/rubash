shopt -u extglob
eval 'printf "%s" @(down|up)'
printf 'eval=%s\n' "$?"
