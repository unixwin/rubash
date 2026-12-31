x=b
for i in 1 2 3; do
  for j in a b; do
    :
    case "$x$i" in
      a*|b*)
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            x+=z
            printf '%s\0' "24:$?:$x"
            (exit 0)
            return 0
          }
          inner "$x" next && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer bx
        trap - DEBUG
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    if (( i > 1 )); then break 2; fi
  done
done
echo "end:$?:$x"
