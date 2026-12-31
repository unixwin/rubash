x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      set -m
      (
        set -T
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        i=0
        while (( i < 2 )); do
          (( ++i ))
          echo "iter:$?:$i"
          if [[ $x = a* ]]; then
            (( n+=1 ))
            printf '%s ' "32:$x:$v"
            false
          else
            echo "no:$x"
          fi
          if [[ $x = b* ]]; then break; fi
        done
        trap - RETURN
        exit 0
      ) &
      wait "$!"
      echo "wait:$?"
    )
    return "$?"
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
