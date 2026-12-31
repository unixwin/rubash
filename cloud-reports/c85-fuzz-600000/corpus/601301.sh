x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    (( $# == 0 )) && {
      case "$x" in
        a*|b*)
          trap 'echo "RETURN:$?:$x"' RETURN
          {
            (( n+=1 ))
            printf '%s ' "2:$x:$1:$#"
            [[ $x = a* ]]
          } &>out
          echo "fd:$?"
          cat out
          trap - RETURN
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    return 3
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
