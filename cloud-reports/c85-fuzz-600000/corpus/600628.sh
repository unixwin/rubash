x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      v=$(
        set -T
        trap 'echo "DEBUG:$?:$x"' DEBUG
        case "$x$1" in
          a*|b*)
            x+=z
            printf '<%s>\n' "22:$x:$i:$j"
            false
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        trap - DEBUG
      )
      echo "sub:$?:$v"
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 3
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
