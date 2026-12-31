x=ax
case "$x$1" in
  a*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if [[ $x = a* ]]; then
          v=$(
            printf '%s ' "59:$x:$i:$j"
            (exit 3)
          )
          echo "sub:$?:$v"
        else
          echo "no:$x"
        fi
        return "$?"
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
