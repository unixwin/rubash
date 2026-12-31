tune() { local blocks=38; ulimit -Sf "$blocks"; }
tune && ulimit -f
