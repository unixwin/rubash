x=a
case "$x$i" in
  [ab]*)
    trap 'echo "EXIT:$?:$x"' EXIT
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local v=$x
          (( n+=1 ))
          printf '%s ' "29:$x:$1:$#"
          false
          return 0
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
