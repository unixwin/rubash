x=ax
for ((i=1;i<=3;i++)); do
  case "$x$1" in
    a|b?)
      [[ -n $x ]] && {
        (
          (
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                x+=z
                printf '%s\n' "38:$x:$v"
                echo "err:$x" >&2
                return "$?"
              }
              inner b && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer bx
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } || echo "fallback:$?"
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  if [[ $x = b* ]]; then continue; fi
  x+=a
done
exit "$?"
