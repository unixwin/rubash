x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x$1" in
      [ab]*)
        i=0
        while (( i < 2 )); do
          (( ++i ))
          for j in a b; do
            v=$(
              (( n+=1 ))
              printf '%s\0' "85:$x"
              false
            )
            echo "sub:$?:$v"
            if (( i == 2 )); then continue 2; fi
            x+=a
          done
        done
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 0
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
