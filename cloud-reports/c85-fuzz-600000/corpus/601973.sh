x=by
case "$x" in
  a*)
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    (
      set -m
      (
        set -o pipefail
        {
          outer() {
            local x=$1
            inner() {
              local x=$1
              (( n+=1 ))
              printf '%s\0' "60:$?:$x"
              :
              return 0
            }
            inner a "$x" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit "$?"
      ) &
      wait %1
      echo "wait:$?"
    )
    trap - RETURN
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
