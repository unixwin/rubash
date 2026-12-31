x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x$i" in
      a|b?)
        {
          v=$(
            (( n+=1 ))
            printf '<%s>\n' "76:$x:$v" >&2
            false
          )
          echo "sub:$?:$v"
        } >>out 2>&1
        echo "fd:$?"
        cat out
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
echo "end:$?:$x"
