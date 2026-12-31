x=by
v=$(
  case "$x$1" in
    [ab]*)
      i=0
      while (( i < 2 )); do
        (( ++i ))
        if (( i > 1 )); then break; fi
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            {
              read -r v
              x+=z
              printf '%s ' "50:$?:$x"
              (( n % 2 ))
            } &>out <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            return "$?"
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer bx
        x+=a
      done
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
exit "$?"
