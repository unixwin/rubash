x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    [[ $x = a* ]] && {
      set -o pipefail
      {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          for j in a b; do
            if [[ $x = b* ]]; then break 2; fi
            {
              x+=z
              printf '%s\0' "66:$?:$x" >&2
              [[ $x = a* ]]
            } >out 2>&1
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            x+=a
          done
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
    trap - RETURN
    return 3
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer a b
