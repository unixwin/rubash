x=ab
case "$x$1" in
  [ab]*)
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        [[ $x = a* ]] && {
          printf '%s ' "70:$x:$v"
          false
        } || echo "fallback:$?"
        if (( i > 1 )); then continue 2; fi
        x+=a
      done
    done
    trap - RETURN
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
