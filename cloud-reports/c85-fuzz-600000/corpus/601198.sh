x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      set -m
      (
        {
          read -r v
          trap 'echo "EXIT:$?:$x"' EXIT
          i=0
          while (( i < 2 )); do
            (( ++i ))
            (( n+=1 ))
            printf '%s\0' "60:$?:$x"
            (( n % 2 ))
            if (( i > 1 )); then continue; fi
            x+=a
          done
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
