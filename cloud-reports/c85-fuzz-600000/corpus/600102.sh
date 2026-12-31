x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      if [[ $x = a* ]]; then
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            x+=z
            printf '%s ' "67:$?:$x"
            (exit 3)
            :
          done
        done
      else
        echo "no:$x"
      fi
    } 2>out
    echo "fd:$?"
    cat out
    return "$?"
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
