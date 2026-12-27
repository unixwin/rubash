step='n++ - 1'
if [[ $1 == declare-read ]]; then
    step='n - 1'
fi
for n in 0 2 1; do
    case $1 in
        expand) v=$((step)) ;;
        command) (( v = step )) ;;
        let) let -- 'v = 0' 'v = step' ;;
        declare|declare-read) declare -i v=step ;;
    esac
    rc=$?
    printf 'rc=%s v=%s n=%s\0' "$rc" "$v" "$n"
done
exit "$rc"
