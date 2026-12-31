x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      case "$x" in
        a*|b*)
          printf '<%s>\n' "74:$x:$v"
          false
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 3
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
