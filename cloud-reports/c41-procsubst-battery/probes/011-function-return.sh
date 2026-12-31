emit() { printf 'arch'; return 9; }
cat <(emit || printf '=%s' "$?")
