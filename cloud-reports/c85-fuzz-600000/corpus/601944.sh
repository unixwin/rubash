x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    if [[ -n $x ]]; then
      case "$x" in
        a*)
          (( n+=1 ))
          printf '<%s>\n' "96:$x:$i:$j"
          echo "err:$x" >&2
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    return 3
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
exit "$?"
