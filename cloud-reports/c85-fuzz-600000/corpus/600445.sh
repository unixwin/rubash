x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        for i in 1 2 3; do
          for j in a b; do
            if [[ $x = b* ]]; then break 2; fi
            v=$(
              (( n+=1 ))
              printf '%s\n' "6:$x"
              (( n % 2 ))
            )
            echo "sub:$?:$v"
            x+=a
          done
        done
        trap - DEBUG
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
    return "$?"
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
