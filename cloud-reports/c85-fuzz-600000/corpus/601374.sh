x=a
v=$(
  case "$x$i" in
    a*)
      for i in 1 2 3; do
        x+=a
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              ! false && {
                (( n+=1 ))
                printf '<%s>\n' "79:$x" >&2
                :
              } || echo "fallback:$?"
              return "$?"
            }
            inner a "$x" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer ab "$x"
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
        if (( i == 2 )); then continue; fi
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
exit "$?"
