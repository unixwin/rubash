x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x$i" in
      a|b?)
        v=$(
          if [[ -n $x ]]; then
            printf '%s\0' "92:$x:$i:$j"
            (( n % 2 ))
          else
            echo "no:$x"
          fi
        )
        echo "sub:$?:$v"
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
