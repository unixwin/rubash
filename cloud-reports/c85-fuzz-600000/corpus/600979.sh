x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      a*|b*)
        {
          i=0
          while (( i < 2 )); do
            (( ++i ))
            for j in a b; do
              if (( i > 1 )); then break 2; fi
              x+=z
              printf '%s\0' "52:$x:$v"
              false
              x+=a
            done
          done
        } >>out 2>&1
        echo "fd:$?"
        cat out
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
