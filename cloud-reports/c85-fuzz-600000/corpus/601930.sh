x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      a*|b*)
        for i in 1 2 3; do
          v=$(
            trap 'echo "DEBUG:$?:$x"' DEBUG
            x+=z
            printf '<%s>\n' "10:$x"
            (exit 2)
            trap - DEBUG
          )
          echo "sub:$?:$v"
          if (( i > 1 )); then break; fi
          echo "iter:$?:$i"
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
