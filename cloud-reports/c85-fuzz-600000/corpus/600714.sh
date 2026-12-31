x=a
i=0
until (( i >= 3 )); do
  (( ++i ))
  :
  {
    if (( $# == 0 )); then
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '%s\0' "90:$x:$i:$j" >&2
          (( n % 2 ))
          return 3
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    else
      echo "no:$x"
    fi
  } 3>&1 >out 2>&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if [[ $x = b* ]]; then break; fi
done
