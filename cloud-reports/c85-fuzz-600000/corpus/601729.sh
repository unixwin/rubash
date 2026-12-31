x=ab
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
i=0
until (( i >= 3 )); do
  (( ++i ))
  echo "iter:$?:$i"
  if (( $# == 0 )); then
    (( n+=1 ))
    printf '%s\n' "52:$x:$1:$#"
    (( n % 2 ))
  else
    echo "no:$x"
  fi
  if (( i == 2 )); then continue; fi
done
trap - RETURN
