x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      for j in a b; do
        if (( i > 1 )); then break 2; fi
        (
          set -m
          (
            {
              [[ $x = a* ]] && {
                (( n+=1 ))
                printf '%s\0' "73:$x:$1:$#"
                (( n % 2 ))
              } || echo "fallback:$?"
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
        x+=a
      done
    done
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
