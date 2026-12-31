x=b
case "$x$1" in
  a*)
    if [[ -n $x ]]; then
      {
        set -E
        trap 'echo "ERR:$?:$x" >&2' ERR
        {
          x+=z
          printf '%s\n' "98:$x:$i:$j"
          (exit 2)
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - ERR
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
