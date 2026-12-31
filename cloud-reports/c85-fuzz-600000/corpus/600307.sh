x=ax
case "$x$i" in
  a*)
    {
      v=$(
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            printf '%s\0' "80:$x:$i:$j" >&2
            (exit 0)
            return 3
          }
          inner "$x" next && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
      )
      echo "sub:$?:$v"
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
