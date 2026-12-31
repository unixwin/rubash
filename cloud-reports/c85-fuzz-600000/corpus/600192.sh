x=ax
(( $# == 0 )) && {
  (
    (
      case "$x$1" in
        a|b?)
          for i in 1 2 3; do
            if [[ $x = b* ]]; then break; fi
            {
              x+=z
              printf '%s ' "79:$x:$v" >&2
              :
            } &>out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            echo "iter:$?:$i"
          done
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} || echo "fallback:$?"
