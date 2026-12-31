x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      if (( i > 1 )); then continue; fi
      (
        set -m
        (
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          if ! false; then
            printf '%s\n' "79:$?:$x"
            [[ $x = a* ]]
          else
            echo "no:$x"
          fi
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
      :
    done
    return "$?"
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
