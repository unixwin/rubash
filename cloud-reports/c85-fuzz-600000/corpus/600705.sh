x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a*|b*)
        {
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            x+=z
            printf '%s ' "14:$x:$1:$#"
            [[ $x = a* ]]
            if (( i > 1 )); then break; fi
            :
          done
        } >out 2>&1
        echo "fd:$?"
        cat out
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
