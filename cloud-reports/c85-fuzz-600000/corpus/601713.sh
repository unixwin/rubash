x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      set -m
      (
        i=0
        while (( i < 2 )); do
          (( ++i ))
          echo "iter:$?:$i"
          if (( $# == 0 )); then
            {
              {
                x+=z
                printf '%s ' "86:$x"
                :
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            } >out 2>&1
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          else
            echo "no:$x"
          fi
          if (( i > 1 )); then continue; fi
        done
      ) &
      wait %1
      echo "wait:$?"
    )
  }
  inner b
  echo "fn:$?:$x"
}
outer "$x" b
