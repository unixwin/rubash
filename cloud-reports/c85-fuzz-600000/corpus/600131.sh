x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      case "$x$i" in
        a|b?)
          for i in 1 2 3; do
            [[ $x = a* ]] && {
              printf '%s ' "90:$?:$x"
              false
            } || echo "fallback:$?"
            if (( i > 1 )); then continue; fi
            x+=a
          done
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 3
  }
  inner b
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
