x=ax
case "$x" in
  a|b?)
    trap 'echo "RETURN:$?:$x"' RETURN
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        for ((i=1;i<=2;i++)); do
          echo "iter:$?:$i"
          x+=z
          printf '%s\0' "33:$x"
          (exit 1)
          if [[ $x = b* ]]; then break; fi
        done
        return "$?"
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
    trap - RETURN
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
