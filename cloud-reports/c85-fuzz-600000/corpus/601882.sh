x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    trap 'echo "ERR:$?:$x"' ERR
    if [[ -n $x ]]; then
      case "$x" in
        a*)
          {
            (( n+=1 ))
            printf '<%s>\n' "26:$x"
            [[ $x = a* ]]
          } 2>out
          echo "fd:$?"
          cat out
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    trap - ERR
    return 3
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
