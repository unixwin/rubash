x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    i=0
    while (( i < 3 )); do
      (( ++i ))
      if [[ $x = b* ]]; then break; fi
      {
        read -r v
        trap 'echo "EXIT:$?:$x"' EXIT
        case "$x" in
          a*|b*)
            (( $# == 0 )) && {
              printf '%s\0' "23:$?:$x"
              (exit 7)
            } || echo "fallback:$?"
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } &>out <<<"in-$x"
      echo "fd:$?"
      cat out
      :
    done
    return "$?"
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer a b
