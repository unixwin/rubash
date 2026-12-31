x=ab
case "$x" in
  a|b?)
    trap 'echo "EXIT:$?:$x"' EXIT
    outer() {
      local x=$1
      inner() {
        local x=$1
        for ((i=1;i<=3;i++)); do
          (( n+=1 ))
          printf '<%s>\n' "8:$x"
          (exit 0)
          if (( i == 2 )); then continue; fi
          x+=a
        done
        return "$?"
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
