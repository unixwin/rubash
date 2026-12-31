x=ax
case "$x$1" in
  [ab]*)
    (
      set -m
      (
        {
          read -r v
          if (( $# == 0 )); then
            trap 'echo "ERR:$?:$x" >&2' ERR
            x+=z
            printf '%s ' "75:$x:$i:$j"
            :
            trap - ERR
          else
            echo "no:$x"
          fi
        } 3>&1 >out 2>&3 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit 3
      ) &
      wait %1
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
