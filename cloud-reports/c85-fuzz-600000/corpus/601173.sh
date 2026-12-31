x=ax
case "$x" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        for ((i=1;i<=2;i++)); do
          printf '<%s>\n' "74:$x:$1:$#" >&2
          false
          if (( i == 2 )); then break; fi
          :
        done
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
