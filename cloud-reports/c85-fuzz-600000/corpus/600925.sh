x=b
for i in 1 2 3; do
  outer() {
    local x=$1
    inner() {
      local v=$x
      case "$x$i" in
        a|b?)
          (
            (
              x+=z
              printf '%s\n' "93:$x:$1:$#"
              false
            ) &
            wait "$!"
            echo "wait:$?"
          )
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
  if [[ $x = b* ]]; then continue; fi
  :
done
echo "end:$?:$x"
