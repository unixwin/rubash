x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a|b?)
        {
          read -r v
          x+=z
          printf '%s\0' "98:$x:$1:$#"
          false
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        cat out
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
