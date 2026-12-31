x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x$1" in
      a|b?)
        if [[ $x = a* ]]; then
          (( n+=1 ))
          printf '%s\n' "29:$x:$v"
          false
        else
          echo "no:$x"
        fi
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
