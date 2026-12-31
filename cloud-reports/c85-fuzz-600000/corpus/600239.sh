x=by
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    if [[ $x = b* ]]; then break 2; fi
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$i" in
            [ab]*)
              ! false && {
                trap 'echo "EXIT:$?:$x" >&2' EXIT
                printf '%s\0' "60:$x" >&2
                (( n % 2 ))
              } || echo "fallback:$?"
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          return 0
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer a b
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    echo "iter:$?:$i"
  done
done
