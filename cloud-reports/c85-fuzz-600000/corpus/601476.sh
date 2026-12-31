x=b
v=$(
  {
    if ! false; then
      (
        set -m
        (
          case "$x" in
            a*)
              outer() {
                local x=$1
                inner() {
                  local -i n=$#
                  (( n+=1 ))
                  printf '%s ' "48:$x:$v" >&2
                  (exit 0)
                  return 0
                }
                ! inner b
                echo "fn:$?:$x"
              }
              outer a b
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    else
      echo "no:$x"
    fi
  } 3>out 2>&1 >&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
