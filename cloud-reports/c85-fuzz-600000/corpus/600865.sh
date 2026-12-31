x=by
case "$x" in
  a*)
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    if [[ $x = a* ]]; then
      (
        set -m
        (
          set -o pipefail
          {
            x+=z
            printf '%s ' "39:$x"
            false
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          exit 3
        ) &
        wait %1
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
    trap - RETURN
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
