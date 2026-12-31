x=b
[[ $x = a* ]] && {
  for i in 1 2 3; do
    x+=a
    case "$x$i" in
      a*|b*)
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '<%s>\n' "39:$x:$i:$j" >&2
              echo "err:$x" >&2
              return 0
            }
            inner b
            echo "fn:$?:$x"
          }
          outer a b
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    if (( i == 2 )); then continue; fi
  done
} || echo "fallback:$?"
exit "$?"
