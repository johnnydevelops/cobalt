// Exercises the Roblox bindings under Lune (@lune/roblox provides the classes).
#include <roblox.hpp>
#include <cstdio>
#include <string>

using namespace rbx;

static void show(const Vector3 &v) { printf("(%.3f, %.3f, %.3f)", v.X, v.Y, v.Z); }

extern "C" COBALT_EXPORT(run) void run() {
    Model model = Model::New();
    model.Name("Stuff");
    Part part = Part::New();
    part.Name("Brick");
    part.Size(Vector3(4, 1, 2));
    part.Position(Vector3(1, 2, 3));
    part.Color(Color3::fromRGB(255, 128, 0));
    part.Anchored(true);
    part.Transparency(0.25);
    part.Material(Enum::Material::Neon);
    part.Parent(model);
    printf("name=%s parent=%s\n", part.Name().c_str(), part.Parent().Name().c_str());
    printf("size="); show(part.Size()); printf(" pos="); show(part.Position()); printf("\n");
    Color3 c = part.Color();
    printf("color=%.3f %.3f %.3f anchored=%d transparency=%.2f\n", c.R, c.G, c.B, part.Anchored(), part.Transparency());
    printf("material is neon: %d\n", part.Material() == Enum::Material::Neon);

    CFrame cf = CFrame(5, 6, 7) * CFrame::Angles(0, 3.14159265358979 / 2, 0);
    part.CFrame(cf);
    CFrame back = part.CFrame();
    printf("cframe pos="); show(back.Position()); printf(" look="); show(back.LookVector()); printf("\n");

    for (int i = 0; i < 3; i++) {
        Part p = Part::New();
        p.Name("P" + std::to_string(i));
        p.Parent(model);
    }
    printf("children:");
    for (const Instance &child : model.GetChildren()) printf(" %s", child.Name().c_str());
    printf("\n");
    Instance found = model.FindFirstChild("P1");
    printf("found %s is BasePart: %d is Model: %d\n", found.Name().c_str(), found.IsA<BasePart>(), (bool)found.Cast<Model>());
    BasePart bp = found.Cast<BasePart>();
    printf("cast size "); show(bp.Size()); printf("\n");
    printf("class=%s full=%s missing=%d\n", part.ClassName().c_str(), part.GetFullName().c_str(), model.FindFirstChild("Nope").IsNil());

    Frame frame = Frame::New();
    frame.Size(UDim2(0.5, 10, 0.25, -4));
    UDim2 u = frame.Size();
    printf("udim2=%.2f %d %.2f %d\n", u.X.Scale, u.X.Offset, u.Y.Scale, u.Y.Offset);

    Value v = part;
    printf("dynamic Name=%s typeof=%s\n", v.Get("Name").AsString().c_str(), v.TypeOf().c_str());
    v.Set("Name", "Renamed");
    printf("renamed: %s\n", part.Name().c_str());
    Value t = Value::Table();
    t.SetIndex(1, 10.0);
    t.SetIndex(2, "x");
    printf("table len=%d\n", t.Length());
    Value math = Value::Global("math");
    printf("math.max=%g\n", math.Get("max").Call(3, 9, 4)[1].AsNumber());

    // signals: a test signal provided by the runner (Lune has no engine events)
    Signal<double, Instance> sig(Value::Global("TestSignal"));
    int fired = 0;
    Connection conn = sig.Connect([&](double n, Instance who) {
        fired++;
        printf("signal %g from %s\n", n, who.Name().c_str());
    });
    sig.Invoke("Fire", 1.5, part);
    sig.Invoke("Fire", 2.5, model);
    conn.Disconnect();
    sig.Invoke("Fire", 3.5, part);
    printf("fired=%d connected=%d\n", fired, conn.Connected());
    double waited = task::wait(0.01);
    printf("waited %d\n", waited > 0);

    part.Destroy();
    printf("after destroy parent=%d\n", part.Parent().IsNil());
    task::delay(0.01, [] { printf("delayed\n"); });
}
