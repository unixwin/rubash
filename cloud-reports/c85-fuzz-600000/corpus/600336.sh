x=b
case "$x$i" in
  [ab]*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if ! false; then
          x+=z
          printf '%s ' "81:$x:$v"
          (( n % 2 ))
        else
          echo "no:$x"
        fi
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
