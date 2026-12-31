trap 'echo $x' 12
f(){ local x=a;kill -12 $$;}
trap f 10
kill -10 $$
:
