x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      [ab]*)
        ! false && {
          x+=z
          printf '%s ' "35:$x:$i:$j"
          [[ $x = a* ]]
        } || echo "fallback:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  }
  inner b
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
