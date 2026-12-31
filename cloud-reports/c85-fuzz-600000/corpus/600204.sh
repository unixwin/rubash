x=by
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            set -o pipefail
            {
              printf '<%s>\n' "75:$x:$i:$j" >&2
              false
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            if (( i == 2 )); then break; fi
            echo "iter:$?:$i"
          done
        } &>out
        echo "fd:$?"
        cat out
        return 0
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
